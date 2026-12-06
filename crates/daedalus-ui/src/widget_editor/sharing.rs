use super::import_review::ImportReview;
use daedalus_proto::workbench::{
    ConflictChoice, MergeConflict, WorkspaceCreationPreview, WorkspaceImportPreview,
};

// Workspace sharing page: the file path, a new workspace root, and the import under review.
#[derive(Clone, Debug, Default)]
pub struct WorkspaceSharing {
    pub active: bool,
    pub path: String,
    pub new_root: String,
    pub creation: Option<WorkspaceCreationPreview>,
    pub import: Option<WorkspaceImportPreview>,
    pub resolutions: std::collections::BTreeMap<String, ConflictChoice>,
    pub(super) review: ImportReview,
}

impl WorkspaceSharing {
    // Drop the previews, the review in flight and the chosen conflict resolutions.
    pub(crate) fn reset(&mut self) {
        self.import = None;
        self.creation = None;
        self.review.token = None;
        self.review.lines.clear();
        self.review.scope = None;
        self.resolutions.clear();
    }

    pub(crate) fn begin_review(&mut self) -> uuid::Uuid {
        let token = uuid::Uuid::new_v4();
        self.review.token = Some(token);
        token
    }

    pub(crate) fn finish_review(&mut self, token: uuid::Uuid) -> bool {
        if !self.active || self.review.token != Some(token) {
            return false;
        }
        self.review.token = None;
        true
    }

    pub(crate) fn conflict(&self) -> Option<&MergeConflict> {
        self.import.as_ref()?.conflicts.first()
    }
}
