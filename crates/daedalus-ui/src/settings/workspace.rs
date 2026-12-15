use super::{Control, SettingsDialog};
use crate::layout::{Divider, PaneSplits};
use daedalus_proto::WorkspaceId;
use daedalus_proto::workbench::WorkspaceDocument;
use std::sync::atomic::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidePanel {
    Upper,
    Lower,
}

impl SidePanel {
    pub(super) const BOTH: [Self; 2] = [Self::Upper, Self::Lower];

    fn default_label(self) -> &'static str {
        match self {
            Self::Upper => "Service (default)",
            Self::Lower => "Runner (default)",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct WorkspaceDraft {
    baseline: Option<WorkspaceValues>,
    pub(super) name: String,
    pub(super) split: bool,
    pub(super) panels: [Option<String>; 2],
    pub(super) width: String,
    pub(super) pending: Option<(WorkspaceId, u64)>,
    pub(super) conflict: bool,
    pub(super) saved: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct WorkspaceValues {
    name: String,
    split: bool,
    panels: [Option<String>; 2],
    column: u16,
}

impl From<&WorkspaceDocument> for WorkspaceValues {
    fn from(document: &WorkspaceDocument) -> Self {
        Self {
            name: document.name.clone(),
            split: document.layout.split_view,
            panels: [
                document.layout.upper_preset.clone(),
                document.layout.lower_preset.clone(),
            ],
            column: (PaneSplits::from_portable(&document.layout).fraction(Divider::Column) * 1000.)
                .round() as u16,
        }
    }
}

impl WorkspaceValues {
    fn width_text(&self) -> String {
        (f64::from(self.column) / 10.).to_string()
    }
}

impl WorkspaceDraft {
    pub(super) fn ready(&self) -> bool {
        self.baseline.is_some()
    }

    fn read(&self) -> Result<WorkspaceValues, (Control, &'static str)> {
        let name = self.name.trim();
        if name.is_empty() || name.chars().any(char::is_control) {
            return Err((Control::WorkspaceName, "Enter a workspace name."));
        }
        let column = self
            .width
            .trim()
            .parse::<f64>()
            .ok()
            .map(|width| width * 10.)
            .filter(|&width| {
                (150. ..=850.).contains(&width) && (width - width.round()).abs() < 1e-8
            })
            .ok_or((Control::WorkspaceSplitWidth, "Use 15–85% in 0.1% steps."))?;
        Ok(WorkspaceValues {
            name: name.into(),
            split: self.split,
            panels: self.panels.clone(),
            column: column.round() as u16,
        })
    }
}

fn conflicts<T: PartialEq>(baseline: &T, draft: &T, current: &T) -> bool {
    draft != baseline && current != baseline && draft != current
}

impl SettingsDialog {
    pub(super) fn panel_presets(&self) -> &[daedalus_proto::Assignment] {
        self.custom
            .state
            .as_ref()
            .map_or(&[], |state| &state.document.assignments)
    }

    pub(super) fn panel_choice_label(&self, panel: SidePanel, index: Option<usize>) -> String {
        let Some(index) = index else {
            return panel.default_label().into();
        };
        let Some(preset) = self.panel_presets().get(index) else {
            return "Missing preset".into();
        };
        format!("{}. {} · {}", index + 1, preset.name, preset.role.label())
    }

    pub(super) fn panel_label(&self, panel: SidePanel) -> String {
        let label = match &self.workspace_draft.panels[panel as usize] {
            None => panel.default_label().into(),
            Some(id) => self
                .panel_presets()
                .iter()
                .position(|p| &p.id == id)
                .map_or_else(
                    || "Missing preset · choose another".into(),
                    |index| self.panel_choice_label(panel, Some(index)),
                ),
        };
        let title = match panel {
            SidePanel::Upper => "Upper panel",
            SidePanel::Lower => "Lower panel",
        };
        format!("{title} · {label}")
    }

    pub fn receive_workspace_settings(&mut self, document: &WorkspaceDocument) {
        let draft = &self.workspace_draft;
        if draft.pending.is_none()
            && !draft.conflict
            && draft.baseline.as_ref().is_none_or(|baseline| {
                draft.name == baseline.name
                    && draft.width == baseline.width_text()
                    && draft.split == baseline.split
                    && draft.panels == baseline.panels
            })
        {
            let current = WorkspaceValues::from(document);
            if draft.baseline.as_ref() != Some(&current) {
                let saved = draft.saved;
                self.load_workspace_values(current);
                self.workspace_draft.saved = saved;
            }
        }
    }

    pub fn reset_workspace_settings(&mut self, document: &WorkspaceDocument) {
        self.load_workspace_values(WorkspaceValues::from(document));
    }

    fn load_workspace_values(&mut self, baseline: WorkspaceValues) {
        let previous = self
            .workspace_draft
            .conflict
            .then(|| self.control_order().collect::<Vec<_>>());
        self.workspace_draft = WorkspaceDraft {
            name: baseline.name.clone(),
            width: baseline.width_text(),
            split: baseline.split,
            panels: baseline.panels.clone(),
            baseline: Some(baseline),
            ..WorkspaceDraft::default()
        };
        if self.focus == Control::WorkspaceLoadCurrent {
            self.set_focus(Control::WorkspaceName);
        } else if matches!(
            self.focus,
            Control::WorkspaceName | Control::WorkspaceSplitWidth
        ) {
            self.from_end = 0;
            self.select_all = false;
        }
        if let Some(previous) = previous {
            self.reconcile_controls(&previous);
        }
    }

    pub fn workspace_settings_update(
        &mut self,
        current: &WorkspaceDocument,
    ) -> Option<WorkspaceDocument> {
        let draft = &self.workspace_draft;
        if draft.conflict {
            return None;
        }
        let baseline = draft.baseline.as_ref()?;
        let mut mine = match draft.read() {
            Ok(values) => values,
            Err((field, message)) => {
                self.error = Some(message.into());
                self.invalid_field = Some(field);
                self.set_focus(field);
                return None;
            }
        };
        if draft.name == baseline.name {
            mine.name.clone_from(&baseline.name);
        }
        let latest = WorkspaceValues::from(current);
        if conflicts(&baseline.name, &mine.name, &latest.name)
            || conflicts(&baseline.split, &mine.split, &latest.split)
            || conflicts(&baseline.column, &mine.column, &latest.column)
        {
            self.workspace_settings_conflict();
            return None;
        }
        let mut document = current.clone();
        if mine.name != baseline.name {
            document.name = mine.name;
        }
        if mine.split != baseline.split {
            document.layout.split_view = mine.split;
        }
        if mine.column != baseline.column && mine.column != latest.column {
            document.layout.splits.insert("column".into(), mine.column);
        }
        for (index, target) in [
            &mut document.layout.upper_preset,
            &mut document.layout.lower_preset,
        ]
        .into_iter()
        .enumerate()
        {
            if conflicts(
                &baseline.panels[index],
                &mine.panels[index],
                &latest.panels[index],
            ) {
                self.workspace_settings_conflict();
                return None;
            }
            if mine.panels[index] != baseline.panels[index] {
                target.clone_from(&mine.panels[index]);
            }
        }
        if document.layout.upper_preset.is_some()
            && document.layout.upper_preset == document.layout.lower_preset
        {
            self.error = Some("Choose a different preset for each panel.".into());
            self.set_focus(Control::PanelPreset(SidePanel::Lower));
            return None;
        }
        Some(document)
    }

    pub fn start_workspace_settings_save(&mut self, workspace: WorkspaceId) -> u64 {
        let token = super::NEXT_SAVE_REQUEST.fetch_add(1, Ordering::Relaxed);
        self.workspace_draft.pending = Some((workspace, token));
        self.workspace_draft.saved = false;
        token
    }

    pub fn finish_workspace_settings_save(&mut self, workspace: WorkspaceId, token: u64) -> bool {
        if self.workspace_draft.pending != Some((workspace, token)) {
            return false;
        }
        self.workspace_draft.pending = None;
        true
    }

    pub fn confirm_workspace_settings_save(&mut self, document: &WorkspaceDocument) {
        self.reset_workspace_settings(document);
        self.workspace_draft.saved = true;
        self.error = None;
    }

    pub fn workspace_settings_conflict(&mut self) {
        let previous = self.control_order().collect::<Vec<_>>();
        self.workspace_draft.conflict = true;
        self.workspace_draft.saved = false;
        self.error = Some("Settings changed. Load current settings.".into());
        self.set_focus(Control::WorkspaceLoadCurrent);
        self.reconcile_controls(&previous);
    }

    pub fn workspace_settings_feedback(&self) -> Option<&'static str> {
        if !self.is_workspace_page() {
            return None;
        }
        if self.workspace_draft.pending.is_some() {
            Some("Saving workspace settings…")
        } else if !self.workspace_draft.ready() {
            Some("Loading workspace settings…")
        } else if self.workspace_draft.saved {
            Some("Workspace settings saved")
        } else {
            None
        }
    }

    pub fn interrupt_workspace_settings_save(&mut self) {
        if self.workspace_draft.pending.take().is_some() && self.open {
            self.error = Some("Connection lost before the workspace save was confirmed.".into());
        }
    }
}
