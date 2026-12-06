#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebarPanel {
    Details,
    RecentActions,
}

impl SidebarPanel {
    pub const ALL: [Self; 2] = [Self::Details, Self::RecentActions];

    pub const fn index(self) -> usize {
        match self {
            Self::Details => 0,
            Self::RecentActions => 1,
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            Self::Details => "Workspace details",
            Self::RecentActions => "Recent actions",
        }
    }

    pub const fn default_label(self) -> &'static str {
        match self {
            Self::Details => "Open workspace details by default",
            Self::RecentActions => "Open recent actions by default",
        }
    }
}
