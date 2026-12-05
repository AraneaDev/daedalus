//! Identifies which workbench request a daemon reply belongs to. Shared by the
//! bridge, the settings dialog and the app state, so it depends on none of them.

use std::path::PathBuf;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum WorkbenchOperation {
    #[default]
    Read,
    Layout(uuid::Uuid),
    Migration,
    StatusEdit(uuid::Uuid),
    WorkspaceSettings(u64),
    PaneWidgets(u64),
    WidgetEdit(uuid::Uuid),
    WidgetMutation {
        action: Box<daedalus_proto::actions_v2::ActionRequest>,
        save_draft: Option<uuid::Uuid>,
    },
    WidgetPreview(uuid::Uuid),
    WidgetRead {
        revision: u64,
        navigation: u64,
    },
    WidgetRefresh {
        revision: u64,
        token: uuid::Uuid,
    },
    WidgetAction {
        widget: String,
        detail_session: uuid::Uuid,
        revision: u64,
        navigation: u64,
    },
    WidgetButton {
        widget: String,
        revision: u64,
        navigation: u64,
        element: Option<usize>,
    },
    ImportPreview(uuid::Uuid),
    DecodeTemplateImport(uuid::Uuid),
    ReviewTemplateImport(uuid::Uuid),
    CommitTemplateImport(uuid::Uuid),
    TemplateRead(uuid::Uuid),
    TemplateWrite(uuid::Uuid),
    Import,
    ImportCreation {
        token: uuid::Uuid,
        navigation: u64,
    },
    Export(PathBuf),
}

impl WorkbenchOperation {
    pub fn widget_save_token(&self) -> Option<uuid::Uuid> {
        match self {
            Self::WidgetEdit(token) => Some(*token),
            Self::WidgetMutation { save_draft, .. } => *save_draft,
            _ => None,
        }
    }

    pub fn template_import_token(&self) -> Option<uuid::Uuid> {
        match self {
            Self::DecodeTemplateImport(token)
            | Self::ReviewTemplateImport(token)
            | Self::CommitTemplateImport(token) => Some(*token),
            _ => None,
        }
    }
}

pub type PresetLaunchResult = Result<Vec<(crate::assignments::Assignment, String)>, String>;
