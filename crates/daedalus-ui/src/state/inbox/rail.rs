use super::{AppState, HashMap, HashSet, Inbox, InboxPane, PaneId, WorkspaceId};
use daedalus_proto::actions_v2::HelperLink;

#[derive(Debug, Clone)]
pub struct AgentRow {
    pub target: InboxPane,
    pub name: String,
    pub detail: String,
    pub pinned: bool,
    parent: Option<PaneId>,
    unseen: bool,
}

impl AgentRow {
    fn order(&self) -> (u8, bool) {
        (self.target.status.rank(), !self.pinned)
    }
}

pub struct AgentGroup {
    pub root: AgentRow,
    pub rows: Vec<AgentRow>,
    pub unseen: usize,
    pub collapsed: bool,
}

impl AgentGroup {
    pub fn visible(&self) -> impl Iterator<Item = &AgentRow> {
        self.rows
            .iter()
            .take(if self.collapsed { 1 } else { self.rows.len() })
    }
}

// One workspace per call. Follow parent IDs, caching the resolved root so
// deep chains stay linear. A repeated node becomes the root of its cycle.
fn agent_groups(rows: &[AgentRow]) -> Vec<AgentGroup> {
    let by_id: HashMap<_, _> = rows.iter().map(|row| (row.target.pane, row)).collect();
    let mut groups = Vec::<AgentGroup>::new();
    let mut roots = HashMap::new();
    let mut indices = HashMap::new();
    for row in rows {
        let mut path = HashSet::new();
        let mut root = row;
        while !roots.contains_key(&root.target.pane)
            && path.insert(root.target.pane)
            && let Some(parent) = root.parent.and_then(|id| by_id.get(&id))
        {
            root = parent;
        }
        root = roots.get(&root.target.pane).copied().unwrap_or(root);
        for id in path {
            roots.insert(id, root);
        }
        let index = *indices.entry(root.target.pane).or_insert_with(|| {
            groups.push(AgentGroup {
                root: root.clone(),
                rows: Vec::new(),
                unseen: 0,
                collapsed: false,
            });
            groups.len() - 1
        });
        let group = &mut groups[index];
        group.unseen += usize::from(row.unseen);
        group.rows.push(row.clone());
    }
    for group in &mut groups {
        group.rows.sort_by_key(AgentRow::order);
    }
    groups
}

impl Inbox {
    pub fn toggle_team(&mut self, workspace: WorkspaceId, pane: PaneId) {
        if !self.collapsed.remove(&(workspace, pane)) {
            self.collapsed.insert((workspace, pane));
        }
    }

    pub fn receive_helpers(&mut self, workspace: WorkspaceId, helpers: Vec<HelperLink>) {
        if let Some(snapshot) = self.snapshots.get_mut(&workspace) {
            snapshot.helpers = helpers;
        }
    }

    pub(super) fn agent_info(
        &self,
        workspace: WorkspaceId,
        pane: PaneId,
    ) -> (Option<&str>, Option<&str>, Option<PaneId>) {
        let Some(snapshot) = self.snapshots.get(&workspace) else {
            return (None, None, None);
        };
        let board = snapshot.panel.snapshot.as_ref();
        let link = snapshot.helpers.iter().find(|link| link.helper == pane);
        let name = board
            .and_then(|board| board.participants.iter().find(|member| member.pane == pane))
            .map(|member| member.name.as_str())
            .or_else(|| link.map(|link| link.name.as_str()))
            .or_else(|| {
                snapshot
                    .helpers
                    .iter()
                    .find(|link| link.parent == pane)
                    .map(|link| link.parent_name.as_str())
            });
        let goal = board
            .and_then(|board| {
                board
                    .tasks
                    .iter()
                    .filter(|task| Some(task.to.as_str()) == name)
                    .min_by_key(|task| !task.claimed)
            })
            .map(|task| task.goal.as_str());
        (name, goal, link.map(|link| link.parent))
    }
}

impl AppState {
    pub fn agent_rail(&self) -> Vec<AgentGroup> {
        let mut groups = Vec::new();
        for ws in self.workspaces_in_sidebar_order() {
            let mut agents = self.agents(ws).peekable();
            if agents.peek().is_none() {
                continue;
            }
            let labels: HashMap<_, _> = self.terminal_tabs(ws).into_iter().collect();
            let workspace = crate::workspace_labels::workspace_display_label(ws, &self.workspaces);
            let rows: Vec<_> = agents
                .map(|target| {
                    let pane = target.pane;
                    let (name, goal, parent) = self.inbox.agent_info(ws.id, pane);
                    AgentRow {
                        pinned: self.panes[&pane].summary.pinned,
                        unseen: target.status.rank() <= 2 && !self.inbox.alerts.is_read(&target),
                        name: name.unwrap_or(&labels[&pane]).into(),
                        detail: goal.map_or_else(
                            || workspace.clone(),
                            |goal| format!("{workspace} · {goal}"),
                        ),
                        parent,
                        target,
                    }
                })
                .collect();
            for mut group in agent_groups(&rows) {
                group.collapsed = group.rows.len() > 1
                    && self
                        .inbox
                        .collapsed
                        .contains(&(ws.id, group.root.target.pane));
                groups.push(group);
            }
        }
        groups.sort_by_key(|group| group.rows[0].order());
        groups
    }
}
