use super::SessionAction;
use daedalus_proto::hosts::SavedLauncher;
use daedalus_proto::{PaneId, WorkspaceId};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MachineChoice {
    Launcher(Box<LauncherChoice>),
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
    Login(Uuid),
    ConfirmLogin(daedalus_proto::hosts::SavedHost),
    Servers(Option<Uuid>),
    ReviewServer(
        Option<daedalus_proto::hosts::SavedHost>,
        Box<daedalus_proto::NamedServerPreview>,
    ),
    DeleteServer(
        Option<daedalus_proto::hosts::SavedHost>,
        Box<daedalus_proto::NamedServerPreview>,
    ),
    CancelServers(Uuid),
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LauncherChoice {
    Add,
    Edit(SavedLauncher),
    ReviewInput(Option<SavedLauncher>),
    ReviewConnect(SavedLauncher),
    ReviewRemove(SavedLauncher),
    Save {
        previous: Option<SavedLauncher>,
        proposed: SavedLauncher,
    },
    Connect(SavedLauncher),
    Remove(SavedLauncher),
}
