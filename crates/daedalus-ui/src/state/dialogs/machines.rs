use super::SessionAction;
use daedalus_proto::{PaneId, WorkspaceId};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MachineChoice {
    Open {
        id: Uuid,
        connection: Option<Uuid>,
        workspace: Option<WorkspaceId>,
        pane: Option<PaneId>,
    },
    Close(Uuid, Uuid),
    Refresh,
    Add,
    Import,
    Name,
    Endpoint(String),
    Save {
        name: String,
        endpoint: String,
    },
    Rename(Uuid),
    SaveName(Uuid),
    Test(Uuid),
    Maintenance(Uuid),
    CancelProbe(Uuid),
    ApplyPackage(daedalus_proto::hosts::SavedHost, String),
    TokenVariable(Uuid),
    SaveTokenVariable(Uuid),
    Review {
        id: Uuid,
        enabled: bool,
    },
    Monitor {
        id: Uuid,
        enabled: bool,
    },
    Remove(Uuid),
    ConfirmRemove(Uuid),
}

#[derive(Clone, Debug)]
pub struct MachinePicker {
    pub title: &'static str,
    pub hint: &'static str,
    pub search: bool,
    pub choices: Vec<SessionAction>,
}
