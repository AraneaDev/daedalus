use daedalus_proto::{PaneId, WorkspaceId, workbench::NamedAction};

#[derive(Clone, Debug)]
pub enum OutputOpener {
    Widget(WidgetActionOrigin),
    WidgetDetails {
        workspace: WorkspaceId,
        widget: Option<String>,
    },
    FailedRun {
        workspace: WorkspaceId,
        pane: PaneId,
        navigation: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WidgetActionOrigin {
    pub(crate) workspace: WorkspaceId,
    pub(crate) widget: String,
    pub(crate) element: Option<usize>,
    pub(crate) action: NamedAction,
}
